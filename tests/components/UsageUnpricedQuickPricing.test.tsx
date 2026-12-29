import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { UsageDashboard } from "@/components/usage/UsageDashboard";
import type { ModelPricing, RequestLog } from "@/types/usage";
import { server } from "../msw/server";
import { renderWithQueryClient } from "../utils/testQueryClient";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: unknown) => {
      if (typeof options === "string") return options;
      if (options && typeof options === "object") {
        const record = options as Record<string, unknown>;
        if (typeof record.defaultValue === "string") {
          return record.defaultValue;
        }
        const values = Object.values(record).map(String);
        return values.length ? `${key}:${values.join(",")}` : key;
      }
      return key;
    },
    i18n: {
      resolvedLanguage: "zh",
      language: "zh",
    },
  }),
}));

vi.mock("sonner", () => ({
  toast: { success: vi.fn(), warning: vi.fn(), error: vi.fn() },
}));

vi.mock("@/hooks/useUsageEventBridge", () => ({
  useUsageEventBridge: () => {},
}));

vi.mock("@/components/usage/UsageTrendChart", () => ({
  UsageTrendChart: () => <div data-testid="usage-trend" />,
}));

vi.mock("@/components/usage/UsageHeatmap", () => ({
  UsageHeatmap: () => <div data-testid="usage-heatmap" />,
}));

describe("UsageDashboard unpriced quick pricing flow", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  async function openQuickPricing(
    pricing: ModelPricing[] = [],
    usage: Partial<RequestLog> = {},
  ) {
    const saved = vi.fn();
    let priced = false;

    const currentLog = (): RequestLog => ({
      requestId: "req-unpriced-1",
      providerId: "p1",
      providerName: "Kimi",
      appType: "kimi",
      model: "kimi/kimi-1218-preview",
      requestModel: "kimi/kimi-1218-preview",
      costMultiplier: "1",
      inputTokens: 1_000_000,
      freshInputTokens: 1_000_000,
      outputTokens: 500_000,
      cacheReadTokens: 0,
      cacheCreationTokens: 0,
      inputCostUsd: priced ? "1.000000" : "0",
      outputCostUsd: priced ? "2.000000" : "0",
      cacheReadCostUsd: "0",
      cacheCreationCostUsd: "0",
      totalCostUsd: priced ? "3.000000" : "0",
      isStreaming: false,
      latencyMs: 1200,
      statusCode: 200,
      createdAt: Math.floor(Date.now() / 1000) - 60,
      dataSource: "kimi_session",
      ...usage,
    });

    const summary = () => ({
      totalRequests: 1,
      totalCost: priced ? "3.000000" : "0",
      totalInputTokens: 1_000_000,
      totalOutputTokens: 500_000,
      totalCacheCreationTokens: 0,
      totalCacheReadTokens: 0,
      successRate: 100,
      realTotalTokens: 1_500_000,
      cacheHitRate: 0,
    });

    server.use(
      http.post("http://tauri.local/get_model_pricing", () =>
        HttpResponse.json(pricing),
      ),
      http.post("http://tauri.local/get_usage_summary", () =>
        HttpResponse.json(summary()),
      ),
      http.post("http://tauri.local/get_usage_summary_by_app", () =>
        HttpResponse.json([{ appType: "kimi", summary: summary() }]),
      ),
      http.post("http://tauri.local/get_usage_first_date", () =>
        HttpResponse.json("2026-12-28"),
      ),
      http.post("http://tauri.local/get_provider_stats", () =>
        HttpResponse.json([
          {
            providerId: "p1",
            appType: "kimi",
            providerName: "Kimi",
            requestCount: 1,
            totalTokens: 1_500_000,
            totalCost: priced ? "3.000000" : "0",
            successRate: 100,
            avgLatencyMs: 1200,
            cacheReadTokens: 0,
            cacheableInputTokens: 1_000_000,
          },
        ]),
      ),
      http.post("http://tauri.local/get_model_stats", () =>
        HttpResponse.json([
          {
            model: "kimi/kimi-1218-preview",
            requestCount: 1,
            totalTokens: 1_500_000,
            totalCost: priced ? "3.000000" : "0",
            avgCostPerRequest: priced ? "3.000000" : "0",
            successRate: 100,
            cacheReadTokens: 0,
            cacheableInputTokens: 1_000_000,
          },
        ]),
      ),
      http.post("http://tauri.local/get_request_logs", () =>
        HttpResponse.json({
          data: [currentLog()],
          total: 1,
          page: 0,
          pageSize: 20,
        }),
      ),
      http.post("http://tauri.local/get_request_detail", () =>
        HttpResponse.json(currentLog()),
      ),
      http.post("http://tauri.local/get_session_usage_last_sync", () =>
        HttpResponse.json(null),
      ),
      http.post("http://tauri.local/sync_session_usage", () =>
        HttpResponse.json({
          imported: 0,
          skipped: 0,
          filesScanned: 0,
          suspectedDuplicates: 0,
          deferredFiles: 0,
          errors: [],
        }),
      ),
      http.post(
        "http://tauri.local/update_model_pricing",
        async ({ request }) => {
          const payload = (await request.json()) as { modelId: string };
          saved(payload);
          priced = payload.modelId.toLowerCase() === currentLog().model;
          return HttpResponse.json(null);
        },
      ),
    );

    const user = userEvent.setup();
    renderWithQueryClient(<UsageDashboard settingsReady={false} />);

    // 1. 点击表格中的未定价记录打开右侧详情抽屉
    const row = await screen.findByText("kimi/kimi-1218-preview");
    await user.click(row);

    const unpricedBtn = await screen.findByRole("button", {
      name: "usage.unpriced",
    });
    expect(unpricedBtn).toBeInTheDocument();

    // 2. 点击「未定价」进入新增定价页，验证模型 ID 预填且焦点落在显示名称
    await user.click(unpricedBtn);
    await screen.findByLabelText("显示名称");
    return { user, saved };
  }

  it("opens add-pricing with pre-filled modelId, returns on cancel, and refreshes costs on save", async () => {
    const { user, saved } = await openQuickPricing();
    const modelIdInput = screen.getByLabelText("模型 ID");
    const displayNameInput = screen.getByLabelText("显示名称");
    expect(modelIdInput).toHaveValue("kimi/kimi-1218-preview");
    expect(displayNameInput).toHaveFocus();

    // 3. 取消（点返回按钮）后直接回到用量页且同一记录详情抽屉保持展开
    await user.click(screen.getByRole("button", { name: "common.back" }));
    expect(
      await screen.findByRole("button", { name: "usage.unpriced" }),
    ).toBeInTheDocument();

    // 4. 再次点击「未定价」，填写其余条目并提交新增
    await user.click(screen.getByRole("button", { name: "usage.unpriced" }));
    await user.type(
      await screen.findByLabelText("显示名称"),
      "Kimi 1218 Preview",
    );
    const inputCost = screen.getByLabelText("输入成本 (每百万 tokens, USD)");
    await user.clear(inputCost);
    await user.type(inputCost, "1");
    const outputCost = screen.getByLabelText("输出成本 (每百万 tokens, USD)");
    await user.clear(outputCost);
    await user.type(outputCost, "4");

    await user.click(screen.getByRole("button", { name: "新增" }));

    // 5. 保存成功后返回展开的详情抽屉，成本和表格同步刷新为已计费金额
    await waitFor(() => {
      expect(saved).toHaveBeenCalledWith({
        modelId: "kimi/kimi-1218-preview",
        displayName: "Kimi 1218 Preview",
        inputCost: "1",
        outputCost: "4",
        cacheReadCost: "0",
        cacheCreationCost: "0",
      });
    });

    const dialog = await screen.findByRole("dialog");
    await waitFor(() => {
      expect(
        within(dialog).queryByRole("button", { name: "usage.unpriced" }),
      ).toBeNull();
      expect(within(dialog).getByText("$3.0000")).toBeInTheDocument();
    });

    const table = screen.getByRole("table", {
      name: "usage.requestLogs",
      hidden: true,
    });
    expect(within(table).getByText("$3.0000")).toBeInTheDocument();

    // 关闭详情抽屉后，表格恢复可见且同样显示新计费金额
    await user.click(
      within(dialog).getByRole("button", { name: "common.close" }),
    );
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    const visibleTable = screen.getByRole("table", {
      name: "usage.requestLogs",
    });
    expect(within(visibleTable).getByText("$3.0000")).toBeInTheDocument();
  });

  it("retains existing rates when adding a missing cache rate", async () => {
    const existing = {
      modelId: "Kimi/Kimi-1218-Preview",
      displayName: "Kimi",
      inputCostPerMillion: "1",
      outputCostPerMillion: "4",
      cacheReadCostPerMillion: "0",
      cacheCreationCostPerMillion: "2",
    };
    const { user, saved } = await openQuickPricing([existing], {
      inputTokens: 0,
      freshInputTokens: 0,
      outputTokens: 0,
      cacheReadTokens: 50000,
    });
    const cache = screen.getByLabelText("缓存读取成本 (每百万 tokens, USD)");
    await user.clear(cache);
    await user.type(cache, "0.5");
    await user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(saved).toHaveBeenCalledWith({
        modelId: existing.modelId,
        displayName: "Kimi",
        inputCost: "1",
        outputCost: "4",
        cacheReadCost: "0.5",
        cacheCreationCost: "2",
      }),
    );
  });

  it("imports catalog prices under the request ID, including its vendor prefix", async () => {
    server.use(
      http.post("http://tauri.local/fetch_models_dev", () =>
        HttpResponse.json(
          JSON.stringify({
            kimi: {
              models: {
                "kimi/kimi-1218-preview": {
                  name: "Kimi Example",
                  cost: { input: 1, output: 4 },
                },
              },
            },
          }),
        ),
      ),
    );
    const { user, saved } = await openQuickPricing([
      {
        modelId: "kimi/kimi-1218-preview",
        displayName: "Old",
        inputCostPerMillion: "0",
        outputCostPerMillion: "0",
        cacheReadCostPerMillion: "0",
        cacheCreationCostPerMillion: "0",
      },
    ]);
    await user.click(
      await screen.findByText("从 models.dev 导入", { selector: "button" }),
    );
    await user.click(await screen.findByText("Kimi Example"));
    await user.click(screen.getByRole("button", { name: "导入" }));
    await waitFor(() =>
      expect(saved).toHaveBeenCalledWith(
        expect.objectContaining({
          modelId: "kimi/kimi-1218-preview",
          inputCost: "1",
          outputCost: "4",
        }),
      ),
    );
  });
});
