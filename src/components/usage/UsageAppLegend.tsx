import { AppGlyph } from "@/components/shell/AppGlyph";
import { isKnownRuntime, runtimeColor, runtimeName } from "./runtimePalette";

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
  testId,
}: {
  apps: string[];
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
            <span className="inline-flex items-center gap-1.5 px-1.5">
              {label}
            </span>
          </li>
        );
      })}
    </ul>
  );
}
