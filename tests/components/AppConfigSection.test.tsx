import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type {
  ResolvedDirectories,
  SettingsFormState,
} from "@/hooks/useSettings";
import type { Settings } from "@/types";
import { AppConfigSection } from "@/components/settings/sections/AppConfigSection";

const renderSection = (managedApps?: string[]) => {
  const settings = { managedApps } as Settings;
  render(
    <AppConfigSection
      settings={settings as SettingsFormState}
      savedSettings={settings}
      resolvedDirs={{} as ResolvedDirectories}
      orderedApps={["claude"]}
      isSaving={false}
      onAutoSave={vi.fn()}
      onDirectoryChange={vi.fn()}
      onBrowseDirectory={vi.fn()}
      onResetDirectory={vi.fn()}
      onSaveDirectories={vi.fn()}
    />,
  );
};

describe("AppConfigSection", () => {
  it("shows an app's own switches while it is enabled", () => {
    renderSection();
    expect(
      screen.getByRole("switch", { name: "settings.skipClaudeOnboarding" }),
    ).toBeInTheDocument();
  });

  it("keeps only the config directory for a disabled app", () => {
    renderSection(["codex"]);
    expect(screen.queryByRole("switch")).not.toBeInTheDocument();
    expect(
      screen.getAllByText("settings.appConfig.configDir").length,
    ).toBeGreaterThan(0);
  });
});
