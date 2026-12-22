import { useTranslation } from "react-i18next";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { SegmentedControl } from "@/components/ui/segmented-control";
import type { AppId } from "@/lib/api/types";
import type { InstalledSkill } from "@/lib/api/skills";

export type AppScope = "enabled" | "disabled" | "all";

export function SkillAppPicker({
  apps,
  active,
  skills,
  onPick,
}: {
  apps: AppId[];
  active: AppId;
  skills: InstalledSkill[];
  onPick: (app: AppId) => void;
}) {
  const { t } = useTranslation();
  return (
    <nav
      aria-label={t("skillsPage.appView.byApp")}
      className="flex shrink-0 gap-1 overflow-auto rounded-panel border border-border bg-sidebar p-1.5 md:w-[190px] md:flex-col"
    >
      {apps.map((app) => (
        <button
          type="button"
          key={app}
          aria-pressed={app === active}
          onClick={() => onPick(app)}
          className="flex h-9 shrink-0 items-center gap-2.5 rounded-control px-2.5 text-start text-body text-fg-2 outline-none hover:bg-subtle focus-visible:ring-2 focus-visible:ring-ring aria-pressed:bg-surface aria-pressed:font-semibold aria-pressed:text-fg-1 aria-pressed:shadow-v7-sm"
        >
          <AppGlyph
            app={app}
            size={16}
            badgeClassName={app === active ? "bg-surface" : "bg-sidebar"}
          />
          <span className="min-w-0 flex-1 truncate">
            {APP_DISPLAY_NAME[app]}
          </span>
          <span className="text-caption tabular-nums text-fg-2">
            {skills.filter((row) => row.apps[app]).length}
          </span>
        </button>
      ))}
    </nav>
  );
}

export function AppScopeFilter({
  app,
  rows,
  scope,
  onChange,
}: {
  app: AppId;
  rows: InstalledSkill[];
  scope: AppScope;
  onChange: (value: AppScope) => void;
}) {
  const { t } = useTranslation();
  const enabled = rows.filter((row) => row.apps[app]).length;
  return (
    <SegmentedControl<AppScope>
      size="sm"
      className="bg-selected tabular-nums"
      aria-label={t("skillsPage.filter.statusHeading")}
      value={scope}
      onValueChange={onChange}
      items={[
        {
          value: "enabled",
          label: t("skillsPage.appView.enabled"),
          trailing: <span className="text-fg-2">{enabled}</span>,
        },
        {
          value: "disabled",
          label: t("skillsPage.appView.disabled"),
          trailing: <span className="text-fg-2">{rows.length - enabled}</span>,
        },
        {
          value: "all",
          label: t("skillsPage.filter.all"),
          trailing: <span className="text-fg-2">{rows.length}</span>,
        },
      ]}
    />
  );
}
