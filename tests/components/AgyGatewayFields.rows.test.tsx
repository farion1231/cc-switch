import { useState } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Form } from "@/components/ui/form";
import { useForm } from "react-hook-form";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  AgyGatewayFields,
  agyGatewayFromSettings,
  agyModelIds,
  type AgyGatewayDraft,
} from "@/components/providers/forms/AgyGatewayFields";

let latest: AgyGatewayDraft | null = null;
let latestMultiplier: string | null = null;

function Harness({
  models,
  caCertPath,
  billingMultiplier,
}: {
  models: string[];
  caCertPath?: string;
  billingMultiplier?: string;
}) {
  const form = useForm();
  const [value, setValue] = useState(() =>
    agyGatewayFromSettings({ gateway: { models, caCertPath } }),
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
          baseUrl="https://relay.example"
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
