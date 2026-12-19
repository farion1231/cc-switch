import { fireEvent, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { renderWithQueryClient } from "../utils/testQueryClient";

it("submits the JoyCode protocol, complete URL and distinct model lines", async () => {
  const submit = vi.fn();
  renderWithQueryClient(
    <ProviderForm
      appId="joycode"
      onSubmit={submit}
      onCancel={vi.fn()}
      submitLabel="Save"
    />,
  );
  expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  fireEvent.change(screen.getByLabelText("provider.name"), {
    target: { value: "Gateway" },
  });
  fireEvent.change(screen.getByRole("combobox"), {
    target: { value: "openai_chat" },
  });
  fireEvent.change(screen.getByLabelText("joycode.requestUrl"), {
    target: { value: "https://gateway.example.test/v1/chat/completions" },
  });
  fireEvent.change(screen.getByLabelText("API Key"), {
    target: { value: "fixture-key" },
  });
  fireEvent.change(screen.getByLabelText("joycode.models"), {
    target: { value: "alpha\n\nbeta" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(submit).toHaveBeenCalledOnce());
  const values = submit.mock.calls[0][0];
  expect(values.name).toBe("Gateway");
  expect(JSON.parse(values.settingsConfig)).toEqual({
    protocol: "openai_chat",
    requestUrl: "https://gateway.example.test/v1/chat/completions",
    apiKey: "fixture-key",
    models: ["alpha", "beta"],
  });
});
