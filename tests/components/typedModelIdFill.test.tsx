import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import type { AppId } from "@/lib/api/types";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";

const toastInfo = vi.hoisted(() => vi.fn());
vi.mock("sonner", () => ({
  toast: { info: toastInfo, error: vi.fn(), success: vi.fn() },
}));
vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea readOnly value={value} />
  ),
}));

const ADD_MODEL =
  /addModel$|addCatalogModel$|^添加模型$|^手动添加$|^Add manually$/;
const MODEL_ID =
  /modelId$|catalogColumnModel$|^模型 ID$|^Model ID$|^实际请求模型$/;

// 补全真的改动了某一行才会提示，所以提示出现就等于参数已经填进去。
const filledToasts = () =>
  toastInfo.mock.calls.filter(([message]) => String(message).includes("model"));

async function openRow(appId: AppId) {
  const user = userEvent.setup();
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId={appId}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={vi.fn()}
      />
    </QueryClientProvider>,
  );
  // CodeBuddy 一张卡只有一个模型，没有「添加」按钮。
  const add = screen.queryAllByRole("button", { name: ADD_MODEL });
  if (add.length > 0) await user.click(add[0]);
  const input = () => {
    const found =
      screen.queryAllByRole("textbox", { name: MODEL_ID })[0] ??
      screen.queryAllByPlaceholderText(MODEL_ID)[0];
    if (!found) throw new Error(`${appId}: no model ID input`);
    return found as HTMLInputElement;
  };
  return { user, input };
}

beforeEach(() => {
  toastInfo.mockClear();
  server.use(
    http.post("http://tauri.local/get_hermes_live_provider_ids", () =>
      HttpResponse.json([]),
    ),
    http.post("http://tauri.local/fetch_models_dev", () =>
      HttpResponse.json(
        JSON.stringify({
          acme: {
            api: "https://api.acme.example/v1",
            models: {
              "model-x": {
                id: "model-x",
                canonical_model_id: "acme/model-x",
                limit: { context: 123456, output: 8192 },
              },
            },
          },
        }),
      ),
    ),
  );
});

describe("typing a model ID", () => {
  it.each<AppId>([
    "codex",
    "opencode",
    "mcode",
    "dsh",
    "openclaw",
    "hermes",
    "kimi",
    "workbuddy",
    "codebuddy",
    "qoder",
    "copilot",
  ])("fills known parameters when leaving the field in %s", async (appId) => {
    const { user, input } = await openRow(appId);
    await user.clear(input());
    await user.type(input(), "model-x");
    expect(filledToasts()).toHaveLength(0);

    await user.tab();

    await waitFor(() => expect(filledToasts()).toHaveLength(1));
  });

  it("does not refill a cleared limit when the field is only visited", async () => {
    const { user, input } = await openRow("codex");
    await user.clear(input());
    await user.type(input(), "model-x");
    await user.tab();
    await waitFor(() => expect(filledToasts()).toHaveLength(1));
    const context = screen.getByDisplayValue("123456");
    fireEvent.change(context, { target: { value: "" } });

    await user.click(input());
    await user.tab();
    await new Promise((resolve) => setTimeout(resolve, 80));

    expect(filledToasts()).toHaveLength(1);
    expect(context).toHaveValue("");
  });
});
