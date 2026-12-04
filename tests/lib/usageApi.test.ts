import { invoke } from "@tauri-apps/api/core";
import { afterEach, describe, expect, it, vi } from "vitest";
import { usageApi } from "@/lib/api/usage";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue(undefined),
}));

const commands = [
  ["get_usage_summary", usageApi.getUsageSummary],
  ["get_usage_summary_by_app", usageApi.getUsageSummaryByApp],
  ["get_usage_trends", usageApi.getUsageTrends],
  ["get_usage_first_date", usageApi.getUsageFirstDate],
  ["get_provider_stats", usageApi.getProviderStats],
  ["get_model_stats", usageApi.getModelStats],
] as const;

describe("usageApi time zone", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.mocked(invoke).mockClear();
  });

  it.each(commands)(
    "%s reads the browser time zone on each call",
    async (command, query) => {
      let timeZone = "Asia/Taipei";
      vi.spyOn(
        Intl.DateTimeFormat.prototype,
        "resolvedOptions",
      ).mockImplementation(
        () => ({ timeZone }) as Intl.ResolvedDateTimeFormatOptions,
      );

      await query();
      expect(invoke).toHaveBeenLastCalledWith(
        command,
        expect.objectContaining({ timeZone }),
      );

      timeZone = "America/Los_Angeles";
      await query();
      expect(invoke).toHaveBeenLastCalledWith(
        command,
        expect.objectContaining({ timeZone }),
      );
    },
  );

  it.each(commands)(
    "%s tolerates an empty or unavailable browser time zone",
    async (command, query) => {
      vi.spyOn(
        Intl.DateTimeFormat.prototype,
        "resolvedOptions",
      ).mockReturnValue({
        timeZone: "",
      } as Intl.ResolvedDateTimeFormatOptions);

      await query();
      expect(invoke).toHaveBeenLastCalledWith(
        command,
        expect.objectContaining({ timeZone: undefined }),
      );

      vi.spyOn(Intl, "DateTimeFormat").mockImplementation(() => {
        throw new Error("Intl unavailable");
      });
      await query();
      expect(invoke).toHaveBeenLastCalledWith(
        command,
        expect.objectContaining({ timeZone: undefined }),
      );
    },
  );
});
