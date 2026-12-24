import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { http, HttpResponse } from "msw";

import { ModelsDevPickerDialog } from "@/components/usage/ModelsDevPickerDialog";
import { server } from "../msw/server";
import { renderWithQueryClient } from "../utils/testQueryClient";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

describe("ModelsDevPickerDialog import", () => {
  it("keeps the stored cache prices when modelinfo.dev has not published them", async () => {
    const saved = vi.fn();
    server.use(
      http.post("http://tauri.local/fetch_modelinfo_dev", () =>
        HttpResponse.json({
          models: JSON.stringify({
            data: [
              {
                id: "qwen4-max",
                owned_by: "alibaba",
                name: "Qwen4-Max",
                prices: [
                  {
                    currency: "USD",
                    unit: "1M_tokens",
                    input: 1.413,
                    output: 4.24,
                    cache_read: null,
                    cache_write: null,
                  },
                ],
              },
            ],
          }),
          vendors: null,
        }),
      ),
      http.post("http://tauri.local/get_model_pricing", () =>
        HttpResponse.json([
          {
            modelId: "qwen4-max",
            displayName: "Qwen4 Max",
            inputCostPerMillion: "1.50",
            outputCostPerMillion: "4.50",
            cacheReadCostPerMillion: "0.075",
            cacheCreationCostPerMillion: "1.875",
          },
        ]),
      ),
      http.post(
        "http://tauri.local/update_model_pricing",
        async ({ request }) => {
          saved(await request.json());
          return HttpResponse.json(null);
        },
      ),
    );
    const onImported = vi.fn();
    const user = userEvent.setup();
    renderWithQueryClient(
      <ModelsDevPickerDialog
        open
        source="modelinfo.dev"
        onClose={() => {}}
        onImported={onImported}
      />,
    );

    const row = await screen.findByRole("button", { name: /Qwen4-Max/ });
    expect(row).toHaveTextContent("$1.413");
    expect(row).toHaveTextContent("—");
    expect(row).not.toHaveTextContent("$0");
    await user.click(row);
    await user.click(
      screen.getByRole("button", {
        name: "导入",
      }),
    );

    await waitFor(() => expect(onImported).toHaveBeenCalled());
    expect(saved).toHaveBeenCalledWith(
      expect.objectContaining({
        modelId: "qwen4-max",
        inputCost: "1.413",
        cacheReadCost: "0.075",
        cacheCreationCost: "1.875",
      }),
    );
  });
});
