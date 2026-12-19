import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  ArrowUpCircle,
  ChevronRight,
  Minus,
  ListFilter,
  AlertTriangle,
} from "lucide-react";
import { MatrixCell } from "@/components/mcp/AppMatrix";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Checkbox } from "@/components/ui/checkbox";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { HoverTip } from "@/components/ui/hover-tip";
import type { InstalledSkill } from "@/lib/api/skills";
import type { AppId } from "@/lib/api/types";
import { cn } from "@/lib/utils";
import { GITHUB_HOST } from "./repoUrl";

// One identity for the filter, search and group. Unrelated hosts can have
// identical owner/name paths. A recorded source never becomes a repository URL.
export function sourceKey(skill: InstalledSkill) {
  if (skill.repoOwner && skill.repoName) {
    const host = skill.repoHost?.toLowerCase() || GITHUB_HOST;
    const path = `${skill.repoOwner}/${skill.repoName}`;
    return `repo:${host === GITHUB_HOST ? path : host + "/" + path}`;
  }
  return skill.sourceId?.trim() ? `site:${skill.sourceId.trim()}` : "local";
}

export function groupBySource(skills: InstalledSkill[]) {
  const groups = new Map<string, InstalledSkill[]>();
  for (const skill of skills) {
    const key = sourceKey(skill);
    const rows = groups.get(key);
    if (rows) rows.push(skill);
    else groups.set(key, [skill]);
  }
  return [...groups].sort(([a], [b]) =>
    a === "local" ? 1 : b === "local" ? -1 : a.localeCompare(b),
  );
}

interface SourceGroupProps {
  label: string;
  rows: InstalledSkill[];
  total: number;
  apps: AppId[];
  selected: Set<string>;
  updates: number;
  failed: number;
  onFilter: () => void;
  focused: boolean;
  expanded: boolean;
  filtered: boolean;
  disabled: boolean;
  onExpand: (expanded: boolean) => void;
  onSelect: () => void;
  onToggle: (app: AppId, enabled: boolean) => void;
  children: () => ReactNode;
}

export function SkillSourceGroup({
  label,
  rows,
  total,
  apps,
  selected,
  updates,
  failed,
  onFilter,
  focused,
  expanded,
  filtered,
  disabled,
  onExpand,
  onSelect,
  onToggle,
  children,
}: SourceGroupProps) {
  const { t } = useTranslation();
  // Filtered sections are keyed by query. Opening a search result must not
  // discard the user's disclosure choices in the unfiltered list.
  const [resultOpen, setResultOpen] = useState(true);
  const open = filtered ? resultOpen : expanded;
  const setOpen = filtered ? setResultOpen : onExpand;
  const picked = rows.filter((row) => selected.has(row.id)).length;
  const count = rows.length;
  const previousFailed = useRef(0);
  useEffect(() => {
    if (failed > previousFailed.current && !open) setOpen(true);
    previousFailed.current = failed;
  }, [failed, open, setOpen]);
  const filterLabel = focused
    ? t("skillsPage.clearFilters")
    : t("skillsPage.groups.only", { name: label });

  return (
    <li className="border-t border-border first:border-t-0">
      <div className="group/source sticky top-11 z-10 flex h-10 items-center bg-sidebar pe-2">
        <div className="sticky left-0 z-[1] flex min-w-0 flex-1 items-center self-stretch bg-sidebar ps-2">
          <span className="flex w-6 shrink-0 justify-center">
            <Checkbox
              aria-label={t("skillsPage.groups.select", { name: label, count })}
              checked={
                picked === count ? true : picked ? "indeterminate" : false
              }
              onCheckedChange={onSelect}
            />
          </span>
          <button
            type="button"
            aria-expanded={open}
            onClick={() => setOpen(!open)}
            title={label}
            className="ms-1 flex h-8 min-w-0 flex-1 items-center gap-2 rounded-control px-1 text-body font-semibold text-fg-1 hover:bg-subtle focus-visible:ring-2 focus-visible:ring-ring"
          >
            <ChevronRight
              aria-hidden
              className={cn(
                "h-4 w-4 shrink-0 transition-transform motion-reduce:transition-none",
                open && "rotate-90",
              )}
            />
            <span className="truncate">{label}</span>
            <span className="shrink-0 text-caption font-medium tabular-nums text-fg-2">
              {count === total ? count : `${count} / ${total}`}
            </span>
            {updates > 0 && (
              <span
                className="flex shrink-0 items-center gap-1 rounded-full bg-warning-soft px-1.5 text-badge text-warning-text"
                aria-label={t("skills.updateAvailable")}
              >
                <ArrowUpCircle aria-hidden className="h-3 w-3" />
                {updates}
              </span>
            )}
            {failed > 0 && (
              <span
                className="flex shrink-0 items-center gap-1 text-caption text-warning-text"
                title={t("appMatrix.pop.failCount", { count: failed })}
              >
                <AlertTriangle className="h-3.5 w-3.5" aria-hidden />
                {failed}
              </span>
            )}
          </button>
        </div>
        {apps.map((app) => {
          const on = rows.filter((row) => row.apps[app]).length;
          const summary = t("appMatrix.pop.count", {
            on,
            total: count,
            noun: t("skillsPage.noun"),
          });
          const name = `${label} · ${APP_DISPLAY_NAME[app]} · ${summary}`;
          if (!on || on === count) {
            const action = t(
              on ? "appMatrix.pop.disableAll" : "appMatrix.pop.enableAll",
            );
            return (
              <MatrixCell
                key={app}
                app={app}
                state={on ? "on" : "off"}
                label={`${name} · ${action}`}
                disabled={disabled}
                onClick={() => onToggle(app, !on)}
              />
            );
          }
          return (
            <DropdownMenu key={app}>
              <HoverTip content={name}>
                <DropdownMenuTrigger asChild>
                  <button
                    type="button"
                    aria-label={name}
                    aria-pressed="mixed"
                    disabled={disabled}
                    className="flex h-7 w-9 shrink-0 items-center justify-center rounded-control focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45"
                  >
                    <Minus
                      aria-hidden
                      strokeWidth={3}
                      className="h-4 w-4 rounded-[4px] bg-action p-0.5 text-action-fg hover:bg-action-hover"
                    />
                  </button>
                </DropdownMenuTrigger>
              </HoverTip>
              <DropdownMenuContent align="end">
                <DropdownMenuLabel>
                  {APP_DISPLAY_NAME[app]} · {summary}
                </DropdownMenuLabel>
                <DropdownMenuItem onSelect={() => onToggle(app, true)}>
                  {t("appMatrix.pop.enableRest", { count: count - on })}
                </DropdownMenuItem>
                <DropdownMenuItem onSelect={() => onToggle(app, false)}>
                  {t("appMatrix.pop.disableAll")}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          );
        })}
        <span className="flex w-10 shrink-0 justify-center">
          <HoverTip content={filterLabel}>
            <button
              type="button"
              aria-label={filterLabel}
              aria-pressed={focused}
              onClick={onFilter}
              className="flex h-7 w-7 items-center justify-center rounded-control text-fg-2 opacity-0 hover:bg-selected focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring aria-pressed:text-action-text aria-pressed:opacity-100 group-hover/source:opacity-100"
            >
              <ListFilter className="h-4 w-4" aria-hidden />
            </button>
          </HoverTip>
        </span>
      </div>
      {open && (
        <ul aria-label={label} className="m-0 list-none p-0">
          {children()}
        </ul>
      )}
    </li>
  );
}
