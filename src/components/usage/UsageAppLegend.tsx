import { AppGlyph } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { isKnownRuntime, runtimeColor, runtimeName } from "./runtimePalette";
import type { AppSpotlight } from "./useAppSpotlight";

export function UsageAppLabel({ app }: { app: string }) {
  return (
    <>
      {isKnownRuntime(app) && (
        <AppGlyph app={app} size={14} badgeClassName="bg-surface" />
      )}
      <span className="min-w-0 break-words">{runtimeName(app)}</span>
    </>
  );
}

export function UsageAppLegend({
  apps,
  spotlight,
  testId,
}: {
  apps: string[];
  spotlight?: AppSpotlight;
  testId?: string;
}) {
  if (apps.length === 0) return null;

  return (
    <ul
      data-testid={testId}
      className="my-0.5 flex list-none flex-wrap gap-x-1 gap-y-0.5 p-0 text-caption text-fg-2"
    >
      {apps.map((app) => {
        const label = (
          <>
            <span
              aria-hidden="true"
              className="h-2 w-2 shrink-0 rounded-[2px]"
              style={{ backgroundColor: runtimeColor(app) }}
            />
            <UsageAppLabel app={app} />
          </>
        );
        return (
          <li key={app} className="min-w-0">
            {spotlight ? (
              <Button
                type="button"
                size="compact"
                variant="quiet"
                aria-pressed={spotlight.pinned === app}
                className={cn(
                  "h-auto min-h-control-sm gap-1.5 whitespace-normal px-1.5 py-0.5 text-start text-caption font-normal",
                  spotlight.active === app && "bg-subtle",
                  spotlight.pinned === app && "border-border-strong",
                )}
                onPointerEnter={(event) => {
                  if (event.pointerType === "mouse") spotlight.setHovered(app);
                }}
                onPointerLeave={(event) => {
                  if (event.pointerType === "mouse") {
                    spotlight.setHovered(undefined);
                  }
                }}
                onFocus={(event) => {
                  if (event.currentTarget.matches(":focus-visible")) {
                    spotlight.setFocused(app);
                  }
                }}
                onBlur={() => spotlight.setFocused(undefined)}
                onClick={() => spotlight.toggle(app)}
              >
                {label}
              </Button>
            ) : (
              <span className="inline-flex items-center gap-1.5 px-1.5">
                {label}
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}
