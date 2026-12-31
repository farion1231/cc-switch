import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { AboutSection } from "@/components/settings/AboutSection";
import { createTestQueryClient } from "../utils/testQueryClient";

const update = vi.hoisted(() => ({
  hasUpdate: false,
  updateInfo: null as {
    currentVersion: string;
    availableVersion: string;
  } | null,
  isChecking: false,
  autoUpdateSupported: true,
  autoUpdateDownloading: false,
  readyUpdate: null as { version: string } | null,
  checkUpdate: vi.fn(async () => false),
  resetDismiss: vi.fn(),
  refreshAutoUpdate: vi.fn(async () => {}),
  startAutoDownload: vi.fn(async () => {}),
}));

const api = vi.hoisted(() => ({
  installUpdateAndRestart: vi.fn(async () => true),
  openPortableUpdateDownload: vi.fn(async () => {}),
  checkUpdates: vi.fn(async () => {}),
  openExternal: vi.fn(async () => {}),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { version?: string }) =>
      options?.version !== undefined ? `${key}:${options.version}` : key,
    i18n: {
      resolvedLanguage: "en",
      language: "en",
    },
  }),
}));

vi.mock("@/contexts/UpdateContext", () => ({
  useUpdate: () => update,
}));

vi.mock("@/lib/api", () => ({
  settingsApi: api,
  providersApi: { updateTrayMenu: vi.fn(async () => {}) },
}));

vi.mock("@/lib/toast", () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}));

vi.mock("@/components/WhatsNewDialog", () => ({
  WhatsNewDialog: () => null,
}));

vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(async () => "4.0.59"),
}));

const AVAILABLE = {
  currentVersion: "4.0.59",
  availableVersion: "9.9.9",
};

async function renderAbout(autoUpdateEnabled = false) {
  render(
    <AboutSection isPortable={false} autoUpdateEnabled={autoUpdateEnabled} />,
  );
  await screen.findByText("common.version v4.0.59");
}

describe("AboutSection update button", () => {
  beforeEach(() => {
    update.hasUpdate = false;
    update.updateInfo = null;
    update.isChecking = false;
    update.autoUpdateSupported = true;
    update.autoUpdateDownloading = false;
    update.readyUpdate = null;
    update.checkUpdate.mockResolvedValue(false);
  });

  it("disables the button and shows download status during auto download", async () => {
    update.hasUpdate = true;
    update.updateInfo = AVAILABLE;
    update.autoUpdateDownloading = true;
    await renderAbout(true);

    const button = screen.getByRole("button", {
      name: "autoUpdate.downloadingInline",
    });
    expect(button).toBeDisabled();
    // 按钮和说明行显示同一句文案
    expect(screen.getAllByText("autoUpdate.downloadingInline")).toHaveLength(2);

    fireEvent.click(button);
    expect(api.installUpdateAndRestart).not.toHaveBeenCalled();
    expect(update.checkUpdate).not.toHaveBeenCalled();
  });

  it("keeps the button clickable to install once an update is available", async () => {
    update.hasUpdate = true;
    update.updateInfo = AVAILABLE;
    await renderAbout();

    const button = screen.getByRole("button", {
      name: "settings.updateTo:9.9.9",
    });
    expect(button).toBeEnabled();

    await userEvent.click(button);
    expect(api.installUpdateAndRestart).toHaveBeenCalledTimes(1);
    expect(update.resetDismiss).toHaveBeenCalled();
  });

  it("disables the button while checking for updates", async () => {
    update.isChecking = true;
    await renderAbout();

    expect(
      screen.getByRole("button", { name: "settings.checking" }),
    ).toBeDisabled();
  });

  it("runs an update check when no update is pending", async () => {
    await renderAbout();

    await userEvent.click(
      screen.getByRole("button", { name: "settings.checkForUpdates" }),
    );
    expect(update.checkUpdate).toHaveBeenCalledTimes(1);
  });

  it("renders the flowing-noise annual report entry button and opens the modal", async () => {
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <AboutSection isPortable={false} autoUpdateEnabled={false} />
      </QueryClientProvider>,
    );
    await screen.findByText("common.version v4.0.59");

    const entryButton = screen.getByRole("button", {
      name: "usage.annualReport.entryButton",
    });
    expect(entryButton).toHaveClass("annual-flow-btn");

    await userEvent.click(entryButton);
    expect(
      await screen.findByRole("dialog", {
        name: /^usage\.annualReport\.shell\.title/,
      }),
    ).toBeInTheDocument();
    client.clear();
  });

  it("hides the annual report entry button when usage feature is disabled", async () => {
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <AboutSection
          isPortable={false}
          autoUpdateEnabled={false}
          usageEnabled={false}
        />
      </QueryClientProvider>,
    );
    await screen.findByText("common.version v4.0.59");

    expect(
      screen.queryByRole("button", {
        name: "usage.annualReport.entryButton",
      }),
    ).not.toBeInTheDocument();
    client.clear();
  });
});
