import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { BackupListSection } from "@/components/settings/BackupListSection";
import { backupsApi } from "@/lib/api";

vi.mock("@/components/settings/BackupStorageSection", () => ({
  BackupStorageSection: () => null,
  formatBytes: String,
}));
vi.mock("@/lib/api", () => ({
  backupsApi: { listDbBackups: vi.fn() },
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

it("distinguishes a failed backup read from an empty directory and retries", async () => {
  vi.mocked(backupsApi.listDbBackups)
    .mockRejectedValueOnce(new Error("Access denied"))
    .mockResolvedValueOnce([]);
  renderList();
  expect(await screen.findByRole("alert")).toHaveTextContent("Access denied");
  expect(screen.queryByText("No backups yet")).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  expect(await screen.findByText("No backups yet")).toBeInTheDocument();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});
