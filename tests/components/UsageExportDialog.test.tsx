import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  t: vi.fn((key: string) => key),
  exportUsageData: vi.fn(),
  success: vi.fn(),
  error: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: mocks.t }),
}));
vi.mock("@/lib/api/usage", () => ({
  usageApi: { exportUsageData: mocks.exportUsageData },
}));
vi.mock("@/lib/toast", () => ({
  toast: { success: mocks.success, error: mocks.error },
}));

import { UsageExportDialog } from "@/components/usage/UsageExportDialog";

const range = {
  preset: "custom" as const,
  customStartDate: 1_000,
  customEndDate: 2_000,
};

function renderDialog(
  overrides: Partial<Parameters<typeof UsageExportDialog>[0]> = {},
) {
  const onClose = vi.fn();
  render(
    <UsageExportDialog
      isOpen
      onClose={onClose}
      appType="codex"
      providerName="prov-a"
      model="gpt-5"
      statusCode={429}
      range={range}
      filterSummary="codex · prov-a · gpt-5 · 429"
      {...overrides}
    />,
  );
  return { onClose };
}

describe("UsageExportDialog", () => {
  beforeEach(() => {
    mocks.exportUsageData.mockReset();
    mocks.success.mockReset();
    mocks.error.mockReset();
    mocks.t.mockClear();
  });

  it("exports the current filters as an Excel workbook by default", async () => {
    mocks.exportUsageData.mockResolvedValue({
      filePath: "/tmp/usage.xlsx",
      format: "xlsx",
      recordCount: 123,
    });
    const { onClose } = renderDialog();

    fireEvent.click(
      screen.getByRole("button", { name: "usage.export.action" }),
    );

    await waitFor(() =>
      expect(mocks.exportUsageData).toHaveBeenCalledWith("xlsx", "filtered", {
        appType: "codex",
        providerName: "prov-a",
        model: "gpt-5",
        statusCode: 429,
        startDate: 1_000,
        endDate: 2_000,
      }),
    );
    await waitFor(() =>
      expect(mocks.success).toHaveBeenCalledWith("usage.export.success"),
    );
    expect(mocks.t).toHaveBeenCalledWith("usage.export.success", {
      count: 123,
      path: "/tmp/usage.xlsx",
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("can export all historical records as CSV and keeps the dialog open when cancelled", async () => {
    mocks.exportUsageData.mockResolvedValue(null);
    const { onClose } = renderDialog();

    fireEvent.click(
      screen.getByRole("radio", { name: "usage.export.formatCsv" }),
    );
    fireEvent.click(
      screen.getByRole("radio", { name: "usage.export.scopeAll" }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "usage.export.action" }),
    );

    await waitFor(() =>
      expect(mocks.exportUsageData).toHaveBeenCalledWith(
        "csv",
        "all",
        undefined,
      ),
    );
    expect(mocks.success).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("shows an error toast when the export fails", async () => {
    mocks.exportUsageData.mockRejectedValue(new Error("disk full"));
    const { onClose } = renderDialog();

    fireEvent.click(
      screen.getByRole("button", { name: "usage.export.action" }),
    );

    await waitFor(() =>
      expect(mocks.error).toHaveBeenCalledWith("usage.export.failed"),
    );
    expect(mocks.t).toHaveBeenCalledWith("usage.export.failed", {
      error: "disk full",
    });
    expect(onClose).not.toHaveBeenCalled();
  });
});
