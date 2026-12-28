import { useState } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { Form } from "@/components/ui/form";
import { useForm } from "react-hook-form";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  fetchModelsForConfig,
  showFetchModelsError,
} from "@/lib/api/model-fetch";
import {
  AgyGatewayFields,
  agyGatewayFromSettings,
  agyModelIds,
  type AgyGatewayDraft,
} from "@/components/providers/forms/AgyGatewayFields";

vi.mock("@/lib/api/model-fetch", () => ({
  fetchModelsForConfig: vi.fn().mockResolvedValue([]),
  showFetchModelsError: vi.fn(),
}));

let latest: AgyGatewayDraft | null = null;
let latestMultiplier: string | null = null;

function Harness({
  models,
  caCertPath,
  billingMultiplier,
  baseUrl = "https://relay.example",
  wireProtocol,
  customHeaders,
}: {
  models: string[];
  caCertPath?: string;
  billingMultiplier?: string;
  baseUrl?: string;
  wireProtocol?: AgyGatewayDraft["wireProtocol"];
  customHeaders?: Record<string, string>;
}) {
  const form = useForm();
  const [value, setValue] = useState(() =>
    agyGatewayFromSettings({
      gateway: { models, caCertPath, wireProtocol, customHeaders },
    }),
  );
  latest = value;
  const [multiplier, setMultiplier] = useState(billingMultiplier ?? "");
  latestMultiplier = multiplier;
  const [queryClient] = useState(() => new QueryClient());
  return (
    <QueryClientProvider client={queryClient}>
      <Form {...form}>
        <AgyGatewayFields
          value={value}
          onChange={setValue}
          apiKey="k"
          baseUrl={baseUrl}
          upstreamStreamMode="auto"
          onUpstreamStreamModeChange={vi.fn()}
          billingMultiplier={multiplier}
          onBillingMultiplierChange={
            billingMultiplier === undefined ? undefined : setMultiplier
          }
        />
      </Form>
    </QueryClientProvider>
  );
}

const ids = () => (latest ? agyModelIds(latest) : []);

describe("Antigravity gateway model rows", () => {
  it.each(["genai", "openai"] as const)(
    "uses only routed %s gateway headers for model discovery",
    async (wireProtocol) => {
      render(
        <Harness
          models={[]}
          wireProtocol={wireProtocol}
          customHeaders={{
            "X-Tenant": " test ",
            "draft-header:1": "draft",
            " aUtHoRiZaTiOn ": "Bearer stale",
            "X-Api-Key": "stale",
            "Copilot-Session-Token": "stale",
            Host: "other.example",
            "X-Goog-Api-Key": wireProtocol === "genai" ? "override" : " ",
          }}
        />,
      );
      const fetch = screen.getByRole("button", {
        name: "providerForm.fetchModels",
      });
      fireEvent.click(fetch);
      await waitFor(() => expect(fetch).toBeEnabled());
      expect(fetchModelsForConfig).toHaveBeenCalledWith(
        "https://relay.example",
        "k",
        false,
        undefined,
        undefined,
        {
          apiFormat:
            wireProtocol === "genai" ? "google-generative-ai" : undefined,
          requestHeaders:
            wireProtocol === "genai"
              ? { "X-Tenant": "test", "X-Goog-Api-Key": "override" }
              : { "X-Tenant": "test" },
        },
      );
    },
  );

  it("does not send OpenAI gateway credentials to the default Google endpoint", () => {
    render(
      <Harness
        models={[]}
        baseUrl=" "
        wireProtocol="openai"
        customHeaders={{ Authorization: "Bearer fixture" }}
      />,
    );
    fireEvent.click(
      screen.getByRole("button", { name: "providerForm.fetchModels" }),
    );
    expect(fetchModelsForConfig).not.toHaveBeenCalled();
    expect(showFetchModelsError).toHaveBeenCalledWith(
      null,
      expect.any(Function),
      { hasApiKey: true, hasBaseUrl: false },
    );
  });

  it("shows the empty hint when no model is set", () => {
    render(<Harness models={[]} />);
    expect(
      screen.getByText("provider.form.agy.modelsEmpty"),
    ).toBeInTheDocument();
  });

  it("marks only the first non-empty ID as default and never promotes a blank row", () => {
    render(<Harness models={["gemini-a", "gemini-b"]} />);
    const first = screen.getByDisplayValue("gemini-a");
    const second = screen.getByDisplayValue("gemini-b");
    fireEvent.change(first, { target: { value: "  " } });
    expect(ids()).toEqual(["gemini-b"]);
    expect(second).toHaveAccessibleDescription(
      "provider.form.agy.defaultModel",
    );
    expect(
      screen.queryByRole("button", {
        name: "provider.form.agy.setDefaultModel",
      }),
    ).not.toBeInTheDocument();

    fireEvent.change(second, { target: { value: "" } });
    expect(
      screen.queryByText("provider.form.agy.defaultModel"),
    ).not.toBeInTheDocument();
    fireEvent.change(first, { target: { value: "gemini-c" } });
    expect(first).toHaveAccessibleDescription("provider.form.agy.defaultModel");
  });

  it("adds, edits, promotes and deletes rows", () => {
    render(<Harness models={["a", "b"]} />);
    expect(
      screen.getByText("provider.form.agy.defaultModel"),
    ).toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", { name: "provider.form.agy.setDefaultModel" }),
    );
    expect(ids()).toEqual(["b", "a"]);

    fireEvent.click(
      screen.getByRole("button", {
        name: /providerForm.addStackModel|手动添加/,
      }),
    );
    const inputs = screen.getAllByRole("textbox", {
      name: "provider.form.agy.models",
    });
    fireEvent.change(inputs[2], { target: { value: "c" } });
    expect(ids()).toEqual(["b", "a", "c"]);

    fireEvent.click(
      screen.getAllByRole("button", { name: "common.delete" })[0],
    );
    expect(ids()).toEqual(["a", "c"]);
  });

  it("suggests the direct Helium ID without rewriting a relay alias", () => {
    render(<Harness models={["gemini-4-helium"]} />);
    const id = screen.getByDisplayValue("gemini-4-helium");
    const hint = "provider.form.agy.effortHeliumIdHint";
    expect(screen.getByText(hint)).toBeVisible();
    expect(id).toHaveAccessibleDescription(
      "provider.form.agy.defaultModel " + hint,
    );
    expect(ids()).toEqual(["gemini-4-helium"]);

    fireEvent.change(id, { target: { value: "gemini-helium" } });
    expect(screen.queryByText(hint)).not.toBeInTheDocument();
    expect(ids()).toEqual(["gemini-helium"]);
  });

  it("edits display name and limits in the expanded options", () => {
    render(<Harness models={["a"]} />);
    fireEvent.click(
      screen.getByRole("button", { name: "provider.form.agy.modelOptions" }),
    );
    fireEvent.change(
      screen.getByRole("textbox", { name: "provider.form.agy.displayName" }),
      { target: { value: "Model A" } },
    );
    fireEvent.change(
      screen.getByRole("textbox", {
        name: "最大输出 Token",
      }),
      { target: { value: "32000" } },
    );
    expect(
      screen.getByText("provider.form.agy.outputNeedsContext"),
    ).toBeInTheDocument();
    fireEvent.change(
      screen.getByRole("textbox", {
        name: "providerForm.tokenLimits.contextWindow",
      }),
      { target: { value: "64000" } },
    );
    expect(
      screen.queryByText("provider.form.agy.outputNeedsContext"),
    ).not.toBeInTheDocument();
    expect(latest?.models[0]).toMatchObject({
      displayName: "Model A",
      maxTokens: "64000",
      maxOutputTokens: "32000",
    });
  });

  it("keeps headers and the CA path folded until one is set", () => {
    render(<Harness models={["a"]} />);
    expect(
      screen.queryByRole("textbox", { name: "provider.form.agy.caCertPath" }),
    ).not.toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: /advancedOptionsToggle/ }),
    );
    fireEvent.change(
      screen.getByRole("textbox", { name: "provider.form.agy.caCertPath" }),
      {
        target: { value: "/ca.pem" },
      },
    );
    expect(latest?.caCertPath).toBe("/ca.pem");
    expect(
      screen.getByText("provider.form.agy.caCertDirectOnly"),
    ).toBeInTheDocument();
  });

  it("edits the fee multiplier in the advanced section like the other routed apps", () => {
    render(<Harness models={["a"]} billingMultiplier="" />);
    fireEvent.click(
      screen.getByRole("button", { name: /advancedOptionsToggle/ }),
    );
    fireEvent.change(
      screen.getByLabelText("供应商费用倍率", { selector: "input" }),
      { target: { value: "0.5" } },
    );
    expect(latestMultiplier).toBe("0.5");
  });

  it("opens the advanced section when a multiplier is already saved", () => {
    render(<Harness models={["a"]} billingMultiplier="2" />);
    expect(
      screen.getByLabelText("供应商费用倍率", { selector: "input" }),
    ).toHaveValue("2");
  });

  it("hides the multiplier when the form does not support it", () => {
    render(<Harness models={["a"]} />);
    fireEvent.click(
      screen.getByRole("button", { name: /advancedOptionsToggle/ }),
    );
    expect(
      screen.queryByLabelText("供应商费用倍率", { selector: "input" }),
    ).not.toBeInTheDocument();
  });

  it("opens the advanced section when a CA path is already saved", () => {
    render(<Harness models={["a"]} caCertPath="/ca.pem" />);
    expect(
      screen.getByRole("textbox", { name: "provider.form.agy.caCertPath" }),
    ).toHaveValue("/ca.pem");
  });
});
