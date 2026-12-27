import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { BackupListSection } from "@/components/settings/BackupListSection";
import { backupsApi } from "@/lib/api";
import { toast } from "@/lib/toast";

vi.mock("@/components/settings/BackupStorageSection", () => ({
  BackupStorageSection: () => null,
  formatBytes: String,
}));
vi.mock("@/lib/api", () => ({
  backupsApi: { listDbBackups: vi.fn(), restoreDbBackup: vi.fn() },
}));
vi.mock("@/lib/toast", () => ({
  toast: { warning: vi.fn(), success: vi.fn(), error: vi.fn() },
}));

function renderList() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <BackupListSection onSettingsChange={vi.fn()} />
    </QueryClientProvider>,
  );
}

it("shows a sync warning with the safety ID after a successful restore", async () => {
  vi.mocked(backupsApi.listDbBackups).mockResolvedValue([
    { filename: "test.db", sizeBytes: 100, createdAt: "2026-01-01" },
  ]);
  vi.mocked(backupsApi.restoreDbBackup).mockResolvedValue({
    backupId: "before",
    warning: "Prompt sync failed",
  });
  renderList();
  fireEvent.click(await screen.findByRole("button", { name: "Restore" }));
  fireEvent.click(
    within(await screen.findByRole("dialog")).getByRole("button", {
      name: "Restore",
    }),
  );
  await waitFor(() =>
    expect(toast.warning).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({
        description: expect.stringMatching(/before[\s\S]*Prompt sync failed/),
      }),
    ),
  );
  expect(toast.success).not.toHaveBeenCalled();
  expect(toast.error).not.toHaveBeenCalled();
});
