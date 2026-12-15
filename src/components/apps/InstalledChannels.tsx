import { useTranslation } from "react-i18next";
import { getToolInstallSourceLabel } from "@/components/settings/ToolInstallRow";

export function InstalledChannels({
  officialClient,
  installs,
}: {
  officialClient: boolean;
  installs?: readonly { source: string }[];
}) {
  const { t } = useTranslation();
  const channels = new Set<string>();
  if (officialClient) channels.add("Official");
  for (const { source } of installs ?? []) {
    if (source === "desktop") {
      if (!officialClient) channels.add(t("appsPage.desktopInstallation"));
    } else {
      const label = getToolInstallSourceLabel(source);
      if (label) channels.add(label);
    }
  }

  return (
    <div className="mb-3 flex shrink-0 flex-wrap items-center gap-2 text-caption text-fg-2">
      <span>{t("appsPage.installAlreadyInstalled")}</span>
      {[...channels].map((channel) => (
        <span
          key={channel}
          className="rounded-full border border-border-strong px-1.5 text-badge"
        >
          {channel === "Official"
            ? t("appsPage.installedFromOfficialClient")
            : channel}
        </span>
      ))}
    </div>
  );
}
