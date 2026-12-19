import { describe, it, expect, vi, beforeEach } from "vitest";
import type { TFunction } from "i18next";
import { showCodexUnifyMigrationFinished } from "@/utils/codexHistorySplitHint";

const successMock = vi.fn();
const errorMock = vi.fn();
vi.mock("@/lib/toast", () => ({
  toast: {
    success: (...args: unknown[]) => successMock(...args),
    error: (...args: unknown[]) => errorMock(...args),
  },
}));

const t = ((key: string, options?: Record<string, unknown>) =>
  options && "count" in options
    ? `${key}:${String(options.previous)}:${String(options.count)}`
    : key) as unknown as TFunction;

describe("showCodexUnifyMigrationFinished", () => {
  beforeEach(() => {
    successMock.mockReset();
    errorMock.mockReset();
  });

  it("tells the user how many sessions moved so they can restart Codex", () => {
    showCodexUnifyMigrationFinished(
      { migratedStateRows: 3986, migratedJsonlFiles: 3732, error: null },
      t,
    );
    expect(successMock).toHaveBeenCalledWith(
      "notifications.codexHistorySplit.migrationFinished:undefined:3986",
      expect.anything(),
    );
    expect(errorMock).not.toHaveBeenCalled();
  });

  it("falls back to the session file count when no state DB was read", () => {
    showCodexUnifyMigrationFinished(
      { migratedStateRows: 0, migratedJsonlFiles: 7 },
      t,
    );
    expect(successMock).toHaveBeenCalledWith(
      "notifications.codexHistorySplit.migrationFinished:undefined:7",
      expect.anything(),
    );
  });

  it("stays quiet when nothing was migrated", () => {
    showCodexUnifyMigrationFinished(
      { migratedStateRows: 0, migratedJsonlFiles: 0 },
      t,
    );
    expect(successMock).not.toHaveBeenCalled();
    expect(errorMock).not.toHaveBeenCalled();
  });

  it("reports a failure instead of a success", () => {
    showCodexUnifyMigrationFinished(
      { migratedStateRows: 0, migratedJsonlFiles: 0, error: "disk full" },
      t,
    );
    expect(errorMock).toHaveBeenCalledWith(
      "notifications.codexHistorySplit.migrationFailed",
      expect.anything(),
    );
    expect(successMock).not.toHaveBeenCalled();
  });
});
