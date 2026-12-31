import type { ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { useAnnualReportData } from "@/components/usage/annual-report/useAnnualReport";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";

const ENDPOINT = "http://tauri.local";

const summary = {
  totalRequests: 1,
  totalCost: "0",
  totalInputTokens: 100,
  totalOutputTokens: 0,
  totalCacheCreationTokens: 0,
  totalCacheReadTokens: 0,
  successRate: 100,
  realTotalTokens: 100,
  cacheHitRate: 0,
};

const dayRow = (date: string) => ({
  date,
  requestCount: 1,
  totalCost: "0",
  totalTokens: 100,
  totalInputTokens: 100,
  totalOutputTokens: 0,
  totalCacheCreationTokens: 0,
  totalCacheReadTokens: 0,
});

describe("useAnnualReportData", () => {
  it("loads hours, activity and per-tool days into the report", async () => {
    // claude 6 天、codex 6 天、gemini 6 天：6 个多工具日，刚好点亮铜
    const days = [1, 2, 3, 4, 5, 6].map((d) => dayRow(`2025-03-0${d}`));
    server.use(
      http.post(`${ENDPOINT}/get_usage_summary_by_app`, () =>
        HttpResponse.json(
          ["claude", "codex", "gemini"].map((appType) => ({
            appType,
            summary,
          })),
        ),
      ),
      http.post(`${ENDPOINT}/get_usage_trends`, async ({ request }) => {
        const { appType } = (await request.json()) as { appType?: string };
        return HttpResponse.json(appType ? days : []);
      }),
      http.post(`${ENDPOINT}/get_usage_hour_distribution`, () =>
        HttpResponse.json({
          from: "2025-03-01",
          hours: [{ hour: 3, tokens: 10, requests: 1 }],
          nights: [{ date: "2025-03-01", tokens: 10 }],
        }),
      ),
      http.post(`${ENDPOINT}/get_agent_activity_summary`, () =>
        HttpResponse.json({
          from: "2025-03-02",
          totals: [{ kind: "command", total: 7, succeeded: 7, failed: 0 }],
          mcpServers: 0,
          mcpTotal: 0,
          skills: 0,
          skillsUsedOnceOrTwice: 0,
          scanning: false,
        }),
      ),
    );

    const client = createTestQueryClient();
    const { result } = renderHook(() => useAnnualReportData(2025, true), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    const report = result.current.data!;
    expect(report.hours?.nightShare).toBe(1);
    expect(report.activity?.commands.total).toBe(7);
    expect(
      report.badges.showcase.find((b) => b.id === "multi_tool_day")?.tier,
    ).toBe("bronze");
    client.clear();
  });
});
